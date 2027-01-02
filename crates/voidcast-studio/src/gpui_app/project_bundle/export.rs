//! Background collector. Only the copy of the workspace is rebased. Both
//! prepare and verify use the normal .voidshow implementation, not a separate
//! project schema. Never traverse folders to guess missing media.
use super::{label, publish, user_files};
use crate::{
    msg::Text,
    resolume::{is_link, plain_path, Source},
    show_file,
    workspace::{StudioMode, StudioWorkspace, DECK_COLUMNS, STAGE_LAYERS},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering},
};

pub(super) const PROJECT: &str = "Show.voidshow";
pub(super) const MANIFEST: &str = "Media.json";
const CANCELLED: u8 = 1;
const PUBLISHING: u8 = 2;

#[derive(Default)]
pub(super) struct Progress {
    state: AtomicU8,
    pub(super) done: AtomicUsize,
    pub(super) total: AtomicUsize,
    bytes: AtomicU64,
}

impl Progress {
    pub(super) fn cancel(&self) {
        let _ = self
            .state
            .compare_exchange(0, CANCELLED, Ordering::AcqRel, Ordering::Acquire);
    }

    pub(super) fn cancelled(&self) -> bool {
        self.state.load(Ordering::Acquire) == CANCELLED
    }

    pub(super) fn publishing(&self) -> bool {
        self.state.load(Ordering::Acquire) == PUBLISHING
    }

    pub(super) fn counts(&self) -> (usize, usize, u64) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
            self.bytes.load(Ordering::Relaxed),
        )
    }

    fn check(&self) -> Result<(), Failure> {
        if self.cancelled() {
            return Err(Failure::new(label::CANCELED));
        }
        Ok(())
    }

    // Only one of cancel and commit can win. No "canceled" toast after a
    // successful publication and no cancellation ignored before the commit.
    fn commit(&self) -> Result<(), Failure> {
        self.state
            .compare_exchange(0, PUBLISHING, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| Failure::new(label::CANCELED))
    }
}

#[derive(Debug)]
pub(super) struct Failure {
    pub reason: Text,
    pub detail: String,
}

impl Failure {
    fn new(reason: Text) -> Self {
        Self {
            reason,
            detail: String::new(),
        }
    }

    fn show(detail: String) -> Self {
        Self {
            reason: label::SHOW,
            detail,
        }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        let reason = match error.kind() {
            io::ErrorKind::AlreadyExists => label::CONFLICT,
            io::ErrorKind::StorageFull => label::FULL,
            _ => label::IO,
        };
        Self {
            reason,
            detail: error.to_string(),
        }
    }
}

#[derive(Debug)]
pub(super) struct Receipt {
    pub path: PathBuf,
    pub files: usize,
    pub reused: usize,
    pub offline: usize,
    pub cue_gap: Option<String>,
    pub bytes: u64,
}

// Human-readable inventory with 1-based desk coordinates. Report only the
// original leaf name, never source drives, user folders or device profiles.
#[derive(Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reference {
    pub deck: u16,
    pub layer: u16,
    pub column: u16,
    // New exports include the absolute cue number too. V1 inventories
    // from before this addition use deck + the original page-local column.
    #[serde(default)]
    pub absolute_column: Option<u16>,
    pub original_name: String,
    pub path: String,
    pub offline: bool,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
}

#[derive(Clone)]
struct Asset {
    path: String,
    hash: String,
    size: u64,
}

#[derive(Default)]
struct Library {
    locations: HashMap<PathBuf, Asset>,
    contents: HashMap<(String, String), Asset>,
    sizes: HashSet<u64>,
}

// Fixed memory per worker. Don't chase a growing or replaced source forever.
pub(super) fn stream(
    source: impl Read,
    mut destination: impl Write,
    size: u64,
    progress: &Progress,
    copying: bool,
) -> Result<String, Failure> {
    let mut input = source.take(size.saturating_add(1));
    let mut buffer = vec![0u8; 512 * 1024];
    let mut hash = Sha256::new();
    let mut total = 0;
    loop {
        progress.check()?;
        let n = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        total += n as u64;
        if total > size {
            return Err(Failure::new(label::CHANGED));
        }
        destination.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
        if copying {
            progress.bytes.fetch_add(n as u64, Ordering::Relaxed);
        }
    }
    if total != size {
        return Err(Failure::new(label::CHANGED));
    }
    Ok(format!("{:x}", hash.finalize()))
}

impl Library {
    fn add(
        &mut self,
        path: &Path,
        stage: &Path,
        progress: &Progress,
    ) -> Result<Option<Asset>, Failure> {
        if let Some(asset) = self.locations.get(path) {
            return Ok(Some(asset.clone()));
        }
        if !plain_path(path) {
            return Err(Failure::new(label::SOURCE));
        }
        let before = match fs::symlink_metadata(path) {
            Ok(m) if m.is_file() && !is_link(&m) => m,
            Ok(_) => return Err(Failure::new(label::SOURCE)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let size = before.len();
        if size == 0 {
            return Err(Failure::new(crate::msg::bundle_verify::EMPTY));
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .ok_or_else(|| Failure::new(label::SOURCE))?
            .to_ascii_lowercase();
        // If the size is new, hash as we copy. If there is a candidate,
        // compare before writing, even when the drive has no room for a
        // temporary duplicate. Keep distinct file formats distinct.
        let candidate = if self.sizes.contains(&size) {
            let hash = stream(File::open(path)?, io::sink(), size, progress, false)?;
            self.contents.get(&(ext.clone(), hash)).cloned()
        } else {
            None
        };
        let asset = if let Some(asset) = candidate {
            asset
        } else {
            let relative = format!("Media/{:03}.{ext}", self.contents.len() + 1);
            let target = stage.join(&relative);
            let mut output = File::create_new(&target)?;
            let hash = stream(File::open(path)?, &mut output, size, progress, true)?;
            output.sync_all()?;
            drop(output);
            // Verify the actual staged bytes, not just the source's digest.
            let readback = stream(File::open(&target)?, io::sink(), size, progress, false)?;
            if readback != hash {
                return Err(Failure::new(label::VERIFY));
            }
            let asset = Asset {
                path: relative,
                hash,
                size,
            };
            self.contents
                .insert((ext, asset.hash.clone()), asset.clone());
            self.sizes.insert(size);
            asset
        };
        let after = fs::symlink_metadata(path)?;
        if !after.is_file()
            || is_link(&after)
            || size != after.len()
            || before.modified().ok() != after.modified().ok()
        {
            return Err(Failure::new(label::CHANGED));
        }
        self.locations.insert(path.to_owned(), asset.clone());
        Ok(Some(asset))
    }
}

pub(super) fn collect(
    mut ws: StudioWorkspace,
    parent: &Path,
    progress: &Progress,
) -> Result<Receipt, Failure> {
    progress.check()?;
    if ws.mode != StudioMode::Authoring || show_file::pending_fx(&ws) {
        return Err(Failure::new(label::SHOW));
    }
    show_file::edit_key(&ws).map_err(Failure::show)?;
    if !parent.is_absolute()
        || parent.to_str().is_none()
        || !plain_path(parent)
        || user_files::protected(parent)
        || !parent.is_dir()
    {
        return Err(Failure::new(label::FOLDER));
    }
    let parent = std::path::absolute(parent)?;
    let destination = publish::destination(&parent)?;
    let stage = tempfile::Builder::new()
        .prefix(".voidcast-part-")
        .tempdir_in(&parent)?;
    let root = stage.path();
    fs::create_dir(root.join("Media"))?;
    let mut library = Library::default();
    let mut inventory = Vec::new();
    let columns = ws.stage_columns();
    let count = ws
        .clip_matrix
        .slots
        .iter()
        .filter(|slot| {
            STAGE_LAYERS.contains(&slot.layer)
                && slot.column < columns
                && (slot.media_path.is_some() || slot.offline_path.is_some())
        })
        .count();
    progress.total.store(count, Ordering::Relaxed);
    for (row, layer) in STAGE_LAYERS.into_iter().enumerate() {
        for col in 0..columns {
            progress.check()?;
            let slot = ws
                .clip_matrix
                .slot_mut(layer, col)
                .ok_or_else(|| Failure::new(label::SHOW))?;
            let (raw, offline) = match (&mut slot.media_path, &mut slot.offline_path) {
                (Some(raw), None) => (raw, false),
                (None, Some(raw)) => (raw, true),
                (None, None) => continue,
                (Some(_), Some(_)) => return Err(Failure::new(label::SOURCE)),
            };
            let normal = raw.replace('\\', "/");
            let path = Path::new(&normal);
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| Failure::new(label::SOURCE))?;
            let foreign = if cfg!(windows) {
                normal.starts_with('/')
            } else {
                normal.contains(':')
            };
            // An explicitly offline pad must never relink to a coincidental
            // namesake or copy a reappearing file without the operator's review.
            let asset = if offline || foreign {
                None
            } else {
                library.add(path, root, progress).map_err(|mut error| {
                    if error.reason != label::CANCELED {
                        error.detail = format!("{name}  {}", error.detail);
                    }
                    error
                })?
            };
            let reference = Reference {
                deck: col / DECK_COLUMNS + 1,
                layer: row as u16 + 1,
                column: col % DECK_COLUMNS + 1,
                absolute_column: Some(col + 1),
                original_name: name.to_owned(),
                path: asset
                    .as_ref()
                    .map(|a| a.path.clone())
                    .unwrap_or_else(|| format!("Offline/{:03}/{name}", inventory.len() + 1)),
                offline: asset.is_none(),
                bytes: asset.as_ref().map(|a| a.size),
                sha256: asset.map(|a| a.hash),
            };
            *raw = root
                .join(&reference.path)
                .to_str()
                .ok_or_else(|| Failure::new(label::FOLDER))?
                .to_owned();
            inventory.push(reference);
            progress.done.fetch_add(1, Ordering::Relaxed);
        }
    }

    progress.check()?;
    // save() reopens and verifies the serialized project. Reject any absolute
    // fallback or unresolved reference that should have been copied.
    let show = show_file::save(&ws, &root.join(PROJECT), None).map_err(Failure::show)?;
    if show.files().count() != inventory.len()
        || show
            .files()
            .zip(&inventory)
            .any(|((row, col, raw, source), item)| {
                item.layer != row + 1
                    || item.deck != col / DECK_COLUMNS + 1
                    || item.column != col % DECK_COLUMNS + 1
                    || item.path != raw
                    || !matches!(
                        (source, item.offline),
                        (Source::Linked(_), false) | (Source::Missing, true)
                    )
            })
    {
        return Err(Failure::new(label::VERIFY));
    }
    let cue_gap = show.bundle_cue_gap().map_err(Failure::show)?;
    let offline = show.missing();
    let files = library.contents.len();
    let bytes = progress.counts().2;
    let reused = inventory.len() - offline - files;
    let report = serde_json::to_vec_pretty(&serde_json::json!({
        "version":1, "show": PROJECT, "files":files, "bytes":bytes,
        "offline":offline, "reused":reused, "references":inventory,
    }))
    .map_err(|_| Failure::new(label::VERIFY))?;
    let manifest = root.join(MANIFEST);
    let mut output = File::create_new(&manifest)?;
    output.write_all(&report)?;
    output.sync_all()?;
    drop(output);
    let mut verified = Vec::with_capacity(report.len());
    File::open(&manifest)?
        .take(report.len() as u64 + 1)
        .read_to_end(&mut verified)?;
    if verified != report || !plain_path(root) {
        return Err(Failure::new(label::VERIFY));
    }
    progress.commit()?;
    publish::exclusive(root, &destination)?;
    // The path no longer names our directory. Disarm TempDir so a new object
    // created at that temporary name cannot be cleaned up by this process.
    let _ = stage.keep();
    Ok(Receipt {
        path: destination.join(PROJECT),
        files,
        offline,
        cue_gap,
        reused,
        bytes,
    })
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    struct Cancel<'a>(&'a Progress);

    impl Write for Cancel<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.cancel();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn bounded_io_and_commit_have_a_single_cancellation_boundary() {
        let task = Progress::default();
        let result = stream(io::repeat(42), Cancel(&task), 2_000_000, &task, true);
        assert_eq!(result.unwrap_err().reason, label::CANCELED);
        assert!(task.counts().2 < 2_000_000);
        assert!(task.commit().is_err());
        let other = Progress::default();
        other.commit().unwrap();
        other.cancel();
        assert!(other.publishing());
    }

    #[test]
    fn full_disk_does_not_count_a_partial_write_as_a_copied_chunk() {
        struct FullDisk;
        impl Write for FullDisk {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::StorageFull.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let task = Progress::default();
        let result = stream(&b"ab"[..], FullDisk, 2, &task, true);
        assert_eq!(result.unwrap_err().reason, label::FULL);
        assert_eq!(task.counts().2, 0);
        assert!(!task.publishing());
    }

    #[test]
    fn growing_and_short_sources_are_not_committed() {
        for size in [1, 3] {
            let error =
                stream(&b"ab"[..], io::sink(), size, &Progress::default(), false).unwrap_err();
            assert_eq!(error.reason, label::CHANGED);
        }
    }
}
