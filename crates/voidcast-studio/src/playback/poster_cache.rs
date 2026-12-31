//! Worker-only, frame-zero BGRA posters. No source reads, playback state,
//! paths on disk, or decoded video frames. All failures are cache misses.
use super::Pixels;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::{ErrorKind, Read, Write},
    path::{Component, Path, PathBuf},
    sync::Arc,
};
use voidcast_native::media::{THUMB_HEIGHT, THUMB_WIDTH};

const MAGIC: &[u8; 8] = b"VCPOST1\0";
const PIXELS: usize = (THUMB_WIDTH * THUMB_HEIGHT * 4) as usize;
const FILE_SIZE: u64 = (MAGIC.len() + 64 + 32 + PIXELS) as u64;
// 256 independent buckets, ~288 MiB total. Never walk the whole cache.
const PER_BUCKET: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Fingerprint(String);

fn local(path: &Path) -> Option<PathBuf> {
    if path.components().any(|p| p == Component::ParentDir) {
        return None;
    }
    let path = std::path::absolute(path).ok()?;
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDriveTypeW(root: *const u16) -> u32;
        }
        let name = path.to_str()?;
        let name = name.strip_prefix(r"\\?\").unwrap_or(name);
        let [letter, b':', b'/' | b'\\', ..] = name.as_bytes() else {
            return None;
        };
        if !letter.is_ascii_alphabetic()
            || !crate::resolume::local_reference(&name.replace('\\', "/"))
            || name
                .split(['/', '\\'])
                .any(|part| part.ends_with(['.', ' ']))
        {
            return None;
        }
        let root = [u16::from(*letter), 58, 92, 0];
        // SAFETY: root is a NUL-terminated UTF-16 drive root. Reject mapped
        // shares before inspecting any directory or source on that drive.
        if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3) {
            return None;
        }
        Some(PathBuf::from(name))
    }
    #[cfg(not(windows))]
    Some(path)
}

fn plain(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Device, offline, recall on open/data access. is_link also rejects
        // all reparse points, not just symlinks.
        if meta.file_attributes() & (0x40 | 0x1000 | 0x40000 | 0x400000) != 0 {
            return false;
        }
    }
    #[cfg(target_os = "macos")]
    if std::os::macos::fs::MetadataExt::st_flags(meta) & 0x4000_0000 != 0 {
        return false; // SF_DATALESS: an unhydrated File Provider object.
    }
    !crate::resolume::is_link(meta)
}

// Check each ancestor before descending into it. Never create source parents.
fn directory(dir: &Path, create: bool) -> Option<()> {
    let mut part = PathBuf::new();
    for component in dir.components() {
        part.push(component.as_os_str());
        if !matches!(component, Component::Normal(_)) {
            continue;
        }
        let m = match fs::symlink_metadata(&part) {
            Err(e) if create && e.kind() == ErrorKind::NotFound => {
                let _ = fs::create_dir(&part);
                fs::symlink_metadata(&part).ok()?
            }
            result => result.ok()?,
        };
        if !plain(&m) || !m.is_dir() {
            return None;
        }
    }
    Some(())
}

/// Check again after decoding, before publishing. Identity is independent
/// of the pad, project and output resolution. Never hydrate a source for a key.
pub(super) fn fingerprint(path: &Path) -> Option<Fingerprint> {
    let path = local(path)?;
    directory(path.parent()?, false)?;
    let meta = fs::symlink_metadata(&path).ok()?;
    if !plain(&meta) || !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let mut h = Sha256::new();
    h.update(MAGIC);
    h.update(THUMB_WIDTH.to_le_bytes());
    h.update(THUMB_HEIGHT.to_le_bytes());
    h.update(meta.len().to_le_bytes());
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    h.update(modified.as_nanos().to_le_bytes());
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        h.update(meta.creation_time().to_le_bytes());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        for value in [
            meta.dev(),
            meta.ino(),
            meta.ctime() as u64,
            meta.ctime_nsec() as u64,
        ] {
            h.update(value.to_le_bytes());
        }
    }
    h.update(path.as_os_str().as_encoded_bytes());
    Some(Fingerprint(format!("{:x}", h.finalize())))
}

fn bucket(home: &Path, key: &Fingerprint, create: bool) -> Option<PathBuf> {
    let dir = local(&home.join("cache/posters-v1").join(&key.0[..2]))?;
    directory(&dir, create)?;
    Some(dir)
}

// A matching filename alone never grants permission to replace/evict.
fn owned(path: &Path, key: &str) -> Option<File> {
    let m = fs::symlink_metadata(path).ok()?;
    if !plain(&m) || !m.is_file() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut header = [0; MAGIC.len() + 64];
    file.read_exact(&mut header).ok()?;
    (header.starts_with(MAGIC) && &header[MAGIC.len()..] == key.as_bytes()).then_some(file)
}

pub(super) fn load_at(home: &Path, key: &Fingerprint) -> Option<Pixels> {
    let path = bucket(home, key, false)?.join(format!("{}.vcp", key.0));
    let mut file = owned(&path, &key.0)?;
    if file.metadata().ok()?.len() != FILE_SIZE {
        return None;
    }
    let mut expected = [0; 32];
    let mut bytes = vec![0; PIXELS];
    file.read_exact(&mut expected).ok()?;
    file.read_exact(&mut bytes).ok()?;
    (Sha256::digest(&bytes)[..] == expected).then(|| (THUMB_WIDTH, THUMB_HEIGHT, Arc::new(bytes)))
}

pub(super) fn store_at(home: &Path, key: &Fingerprint, (w, h, bytes): &Pixels) -> Option<()> {
    if (*w, *h) != (THUMB_WIDTH, THUMB_HEIGHT) || bytes.len() != PIXELS {
        return None;
    }
    let dir = bucket(home, key, true)?;
    let path = dir.join(format!("{}.vcp", key.0));
    let replace = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        _ => {
            owned(&path, &key.0)?;
            true
        }
    };
    let mut temp = tempfile::NamedTempFile::new_in(&dir).ok()?;
    temp.write_all(MAGIC).ok()?;
    temp.write_all(key.0.as_bytes()).ok()?;
    temp.write_all(&Sha256::digest(&**bytes)).ok()?;
    temp.write_all(bytes).ok()?;
    if replace {
        temp.persist(&path).ok()?;
    } else {
        temp.persist_noclobber(&path).ok()?;
    }
    trim(&dir, key);
    Some(())
}

fn trim(dir: &Path, keep: &Fingerprint) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut old: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let id = path.file_name()?.to_str()?.strip_suffix(".vcp")?;
            if id.len() != 64
                || !id.starts_with(&keep.0[..2])
                || id == keep.0
                || !id.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
            {
                return None;
            }
            let time = owned(&path, id)?.metadata().ok()?.modified().ok()?;
            Some((time, path))
        })
        .collect();
    old.sort_unstable_by_key(|(time, _)| std::cmp::Reverse(*time));
    for (_, path) in old.into_iter().skip(PER_BUCKET - 1) {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, PathBuf, Fingerprint, Pixels) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let path = home.join("鼓点.mov");
        fs::write(&path, b"media").unwrap();
        let key = fingerprint(&path).unwrap();
        let image = (THUMB_WIDTH, THUMB_HEIGHT, Arc::new(vec![0x92; PIXELS]));
        (dir, home, key, image)
    }

    #[test]
    fn poster_round_trip_and_source_invalidation() {
        let (_dir, home, key, image) = fixture();
        let path = home.join("鼓点.mov");
        assert!(load_at(&home, &key).is_none());
        assert!(!home.join("cache").exists());
        store_at(&home, &key, &image).unwrap();
        assert_eq!(load_at(&home, &fingerprint(&path).unwrap()), Some(image));
        assert!(load_at(&home.join("Practice"), &key).is_none());
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000))
            .unwrap();
        drop(file);
        let updated = fingerprint(&path).unwrap();
        assert_ne!(key, updated);
        assert!(load_at(&home, &updated).is_none());
        fs::write(&path, b"replaced").unwrap();
        assert_ne!(updated, fingerprint(&path).unwrap());
        fs::remove_file(&path).unwrap();
        assert!(fingerprint(&path).is_none());
        assert!(fingerprint(&home).is_none());
    }

    #[test]
    fn bad_dimensions_truncation_excess_and_payload_damage_are_misses() {
        let (_dir, home, key, pixels) = fixture();
        assert!(store_at(&home, &key, &(1, 1, pixels.2.clone())).is_none());
        assert!(store_at(&home, &key, &(THUMB_WIDTH, THUMB_HEIGHT, Arc::new(vec![]))).is_none());
        store_at(&home, &key, &pixels).unwrap();
        let path = bucket(&home, &key, false)
            .unwrap()
            .join(format!("{}.vcp", key.0));
        for size in [FILE_SIZE - 1, FILE_SIZE + 1] {
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(size)
                .unwrap();
            assert!(load_at(&home, &key).is_none());
            store_at(&home, &key, &pixels).unwrap();
        }
        let mut data = fs::read(&path).unwrap();
        *data.last_mut().unwrap() ^= 1;
        fs::write(&path, data).unwrap();
        assert!(load_at(&home, &key).is_none());
        store_at(&home, &key, &pixels).unwrap();
        assert_eq!(load_at(&home, &key), Some(pixels));
    }

    #[test]
    fn quota_and_repair_never_take_over_foreign_files() {
        let (_dir, home, key, pixels) = fixture();
        let dir = bucket(&home, &key, true).unwrap();
        let foreign = dir.join(format!("{}.vcp", key.0));
        fs::write(&foreign, b"unrelated").unwrap();
        assert!(store_at(&home, &key, &pixels).is_none());
        let mut keys = Vec::new();
        for i in 0..PER_BUCKET + 3 {
            let next = Fingerprint(format!("{}{:062x}", &key.0[..2], i));
            store_at(&home, &next, &pixels).unwrap();
            keys.push(next);
        }
        assert_eq!(
            keys.iter().filter(|k| load_at(&home, k).is_some()).count(),
            PER_BUCKET
        );
        assert_eq!(load_at(&home, keys.last().unwrap()), Some(pixels));
        assert_eq!(fs::read(foreign).unwrap(), b"unrelated");
    }

    #[test]
    fn unavailable_cache_and_redirected_parents_do_not_write_outside_home() {
        let (_dir, home, key, pixels) = fixture();
        fs::write(home.join("cache"), b"blocked").unwrap();
        assert!(store_at(&home, &key, &pixels).is_none());
        let link = home.join("redirect");
        #[cfg(windows)]
        if std::os::windows::fs::symlink_dir(&home, &link).is_err() {
            return; // Making symlinks requires Developer Mode on some PCs.
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&home, &link).unwrap();
        assert!(fingerprint(&link.join("鼓点.mov")).is_none());
        assert!(store_at(&link.join("profile"), &key, &pixels).is_none());
        assert!(!home.join("profile").exists());
    }

    #[cfg(windows)]
    #[test]
    fn offline_and_nonlocal_windows_sources_are_not_candidates() {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        for path in [
            r"\\server\share\a.mov",
            r"\\?\UNC\server\share\a.mov",
            r"C:\video.mov:side",
        ] {
            assert!(local(Path::new(path)).is_none());
        }
        let (_dir, home, _, _) = fixture();
        let path = home.join("placeholder.mov");
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .attributes(0x1000)
            .open(&path)
            .unwrap();
        file.write_all(b"placeholder").unwrap();
        drop(file);
        if fs::symlink_metadata(&path).unwrap().file_attributes() & 0x1000 != 0 {
            assert!(fingerprint(&path).is_none());
        }
    }
}
